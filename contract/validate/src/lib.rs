//! Stage 2 VM plan & bytecode lowering validator (`LLP 1196` D5a).
#![forbid(unsafe_code)]

pub mod dag;

use contract_syntax::{BinOp, Expanded, Expr, File, Stmt, TemplatePart, TypeExpr, UnOp};
use dag::{BodyObs, DagArena, DagNode, EffectObs, NodeId};
use exact_plan::{bytes::Reader, Code, Opcode, Plan, Stdlib, StrId, TypeKind};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyVerdict {
    Validated {
        body: String,
        instructions: usize,
        dag_nodes: usize,
    },
    Mismatch {
        body: String,
        detail: String,
    },
    Unknown {
        body: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanValidationReport {
    pub verdicts: Vec<BodyVerdict>,
}

impl PlanValidationReport {
    pub fn require_all_validated(&self) -> Result<(), Vec<String>> {
        let issues: Vec<String> = self
            .verdicts
            .iter()
            .filter_map(|v| match v {
                BodyVerdict::Validated { .. } => None,
                BodyVerdict::Mismatch { body, detail } => {
                    Some(format!("mismatch `{body}`: {detail}"))
                }
                BodyVerdict::Unknown { body, reason } => {
                    Some(format!("unknown `{body}`: {reason}"))
                }
            })
            .collect();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(issues)
        }
    }

    pub fn mismatches(&self) -> Vec<String> {
        self.verdicts
            .iter()
            .filter_map(|v| match v {
                BodyVerdict::Mismatch { body, detail } => {
                    Some(format!("mismatch `{body}`: {detail}"))
                }
                _ => None,
            })
            .collect()
    }
}

pub fn validate_plan(file: &File, expanded: &Expanded, plan: &Plan) -> PlanValidationReport {
    validate_plan_with_mode(file, expanded, plan, true)
}

struct PlanIdx {
    slots: BTreeMap<String, u32>,
    derives: BTreeMap<String, u32>,
    resources: BTreeMap<String, u32>,
    mutations: BTreeMap<String, u32>,
    str_slots: BTreeSet<u32>,
}

impl PlanIdx {
    fn from_plan(plan: &Plan) -> Self {
        let idx = |it: Vec<String>| {
            it.into_iter()
                .enumerate()
                .map(|(i, s)| (s, i as u32))
                .collect()
        };
        Self {
            slots: idx(plan.slots.iter().map(|s| plan.str(s.name).into()).collect()),
            derives: idx(plan
                .derives
                .iter()
                .map(|d| plan.str(d.name).into())
                .collect()),
            resources: idx(plan
                .resources
                .iter()
                .map(|r| plan.str(r.name).into())
                .collect()),
            mutations: idx(plan
                .mutations
                .iter()
                .map(|m| plan.str(m.name).into())
                .collect()),
            str_slots: plan
                .slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    matches!(plan.types[s.ty.0 as usize].kind, TypeKind::String).then_some(i as u32)
                })
                .collect(),
        }
    }
}

pub fn validate_plan_with_mode(
    _file: &File,
    expanded: &Expanded,
    plan: &Plan,
    hash_cons: bool,
) -> PlanValidationReport {
    let (root, px, empty) = (&expanded.root, PlanIdx::from_plan(plan), BTreeSet::new());
    let mut verdicts = Vec::new();
    for d in &root.derives {
        let Some(&did) = px.derives.get(&d.name) else {
            continue;
        };
        let (mut arena, ctx) = (
            DagArena::new(hash_cons),
            AstCtx::new(&px, BTreeMap::new(), BTreeSet::new()),
        );
        let ast = eval_ast_expr(&mut arena, &ctx, &d.expr).map(|return_val| BodyObs {
            return_val,
            writes: BTreeMap::new(),
            writes_mask: BTreeMap::new(),
            effects: vec![],
            write_allowlist_ok: true,
            post_store_load_ok: true,
            instructions: 0,
            dag_nodes: arena.created,
        });
        let vm = eval_vm_body(&mut arena, plan, plan.derives[did as usize].body, &empty);
        verdicts.push(compare_verdict(
            &arena,
            format!("derive {}", d.name),
            ast,
            vm,
            &empty,
        ));
    }
    for a in &root.actions {
        let Some(row) = plan.actions.iter().find(|row| plan.str(row.name) == a.name) else {
            continue;
        };
        let declared: BTreeSet<u32> = row.writes.iter().map(|w| plan.write(w).slot.0).collect();
        let params = a
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.clone(), i as u16))
            .collect();
        let str_params = a
            .params
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                matches!(&p.ty, Some(TypeExpr::Named(n, _)) if n == "string").then_some(i as u16)
            })
            .collect();
        let (mut arena, mut ctx) = (
            DagArena::new(hash_cons),
            AstCtx::new(&px, params, str_params),
        );
        let (cond, mut effects) = (arena.mk(DagNode::Bool(true)), Vec::new());
        let ast =
            eval_ast_stmts(&mut arena, &mut ctx, &a.body, cond, &mut effects).map(|()| BodyObs {
                return_val: arena.mk(DagNode::Unit),
                writes: ctx.slot_vals.clone(),
                writes_mask: ctx.writes_mask.clone(),
                effects,
                write_allowlist_ok: true,
                post_store_load_ok: true,
                instructions: 0,
                dag_nodes: arena.created,
            });
        let vm = eval_vm_body(&mut arena, plan, row.body, &declared);
        verdicts.push(compare_verdict(
            &arena,
            format!("action {}", a.name),
            ast,
            vm,
            &declared,
        ));
    }
    PlanValidationReport { verdicts }
}

fn compare_verdict(
    arena: &DagArena,
    body: String,
    ast: Result<BodyObs, String>,
    vm: Result<BodyObs, String>,
    decl: &BTreeSet<u32>,
) -> BodyVerdict {
    match (ast, vm) {
        (Ok(a), Ok(v)) => match arena.structurally_equal(&a, &v, decl) {
            Ok(()) => BodyVerdict::Validated {
                body,
                instructions: v.instructions,
                dag_nodes: v.dag_nodes,
            },
            Err(detail) => BodyVerdict::Mismatch { body, detail },
        },
        (Err(reason), _) | (_, Err(reason)) => BodyVerdict::Unknown { body, reason },
    }
}

struct AstCtx<'a> {
    px: &'a PlanIdx,
    params: BTreeMap<String, u16>,
    str_params: BTreeSet<u16>,
    locals: BTreeMap<String, NodeId>,
    slot_vals: BTreeMap<u32, NodeId>,
    writes_mask: BTreeMap<u32, NodeId>,
}

impl<'a> AstCtx<'a> {
    fn new(px: &'a PlanIdx, params: BTreeMap<String, u16>, str_params: BTreeSet<u16>) -> Self {
        Self {
            px,
            params,
            str_params,
            locals: BTreeMap::new(),
            slot_vals: BTreeMap::new(),
            writes_mask: BTreeMap::new(),
        }
    }
    fn is_str(&self, arena: &DagArena, id: NodeId) -> bool {
        match arena.node(id) {
            DagNode::Str(_) | DagNode::Concat(_, _) => true,
            DagNode::Param(p) => self.str_params.contains(p),
            DagNode::Slot(s) => self.px.str_slots.contains(s),
            _ => false,
        }
    }
}

fn eval_ast_stmts(
    arena: &mut DagArena,
    ctx: &mut AstCtx<'_>,
    stmts: &[Stmt],
    pc: NodeId,
    eff: &mut Vec<(NodeId, EffectObs)>,
) -> Result<(), String> {
    let saved = ctx.locals.clone();
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, expr, .. } => {
                let v = eval_ast_expr(arena, ctx, expr)?;
                ctx.locals.insert(name.clone(), v);
            }
            Stmt::Assign { target, expr, .. } => {
                let &sid = ctx
                    .px
                    .slots
                    .get(target)
                    .ok_or_else(|| format!("unknown slot `{target}`"))?;
                let v = eval_ast_expr(arena, ctx, expr)?;
                ctx.slot_vals.insert(sid, v);
                ctx.writes_mask.insert(sid, arena.mk(DagNode::Bool(true)));
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                let (c, before, before_m) = (
                    eval_ast_expr(arena, ctx, cond)?,
                    ctx.slot_vals.clone(),
                    ctx.writes_mask.clone(),
                );
                let (tc, nc) = (arena.mk_and(pc, c), arena.mk_not(c));
                eval_ast_stmts(arena, ctx, then, tc, eff)?;
                let then_w = std::mem::replace(&mut ctx.slot_vals, before.clone());
                let then_m = std::mem::replace(&mut ctx.writes_mask, before_m.clone());
                let ec = arena.mk_and(pc, nc);
                eval_ast_stmts(arena, ctx, otherwise, ec, eff)?;
                let else_w = ctx.slot_vals.clone();
                let else_m = ctx.writes_mask.clone();
                ctx.slot_vals = arena.merge_writes(c, &before, &then_w, &else_w);
                ctx.writes_mask = arena.merge_writes_mask(c, &before_m, &then_m, &else_m);
            }
            Stmt::Command { name, args, .. } => {
                let vs = eval_ast_list(arena, ctx, args)?;
                eff.push((pc, EffectObs::Command(name.clone(), vs)));
            }
            Stmt::Send {
                target,
                source,
                args,
                ..
            } => {
                if matches!(
                    source.as_str(),
                    "startActivity" | "updateActivity" | "endActivity"
                ) {
                    return Err("activity send descriptor outside Stage 2".into());
                }
                let &mid = ctx
                    .px
                    .mutations
                    .get(target)
                    .ok_or_else(|| format!("unknown mutation `{target}`"))?;
                let vs = eval_ast_list(arena, ctx, args)?;
                eff.push((pc, EffectObs::Send(mid, source.clone(), vs)));
            }
            Stmt::Refresh { target, .. } => {
                let &rid = ctx
                    .px
                    .resources
                    .get(target)
                    .ok_or_else(|| format!("unknown resource `{target}`"))?;
                eff.push((pc, EffectObs::Refresh(rid)));
            }
            Stmt::Call { body, .. } => eval_ast_stmts(arena, ctx, body, pc, eff)?,
            Stmt::Match { .. } | Stmt::MatchArms { .. } => {
                return Err("statement `match` outside Stage 2".into())
            }
        }
    }
    ctx.locals = saved;
    Ok(())
}

fn eval_ast_list(
    arena: &mut DagArena,
    ctx: &AstCtx<'_>,
    xs: &[Expr],
) -> Result<Vec<NodeId>, String> {
    xs.iter().map(|e| eval_ast_expr(arena, ctx, e)).collect()
}

fn bin_code(op: BinOp) -> Option<u8> {
    Some(match op {
        BinOp::Add => 0,
        BinOp::Sub => 1,
        BinOp::Mul => 2,
        BinOp::Div => 3,
        BinOp::Rem => 4,
        BinOp::Eq => 5,
        BinOp::Ne => 6,
        BinOp::Lt => 7,
        BinOp::Le => 8,
        BinOp::Gt => 9,
        BinOp::Ge => 10,
        BinOp::And | BinOp::Or => return None,
    })
}

fn eval_ast_expr(arena: &mut DagArena, ctx: &AstCtx<'_>, expr: &Expr) -> Result<NodeId, String> {
    match expr {
        Expr::Number(n, _) => Ok(arena.mk(DagNode::Number(n.to_bits()))),
        Expr::Bool(b, _) => Ok(arena.mk(DagNode::Bool(*b))),
        Expr::Str(s, _) => Ok(arena.mk(DagNode::Str(s.clone()))),
        Expr::None(_) => Ok(arena.mk(DagNode::None)),
        Expr::Some(x, _) => {
            let v = eval_ast_expr(arena, ctx, x)?;
            Ok(arena.mk(DagNode::Some(v)))
        }
        Expr::Typed(x, ..) | Expr::ParseId { expr: x, .. } => eval_ast_expr(arena, ctx, x),
        Expr::Ident(n, _) => {
            if let Some(&v) = ctx.locals.get(n) {
                Ok(v)
            } else if let Some(&p) = ctx.params.get(n) {
                Ok(arena.mk(DagNode::Param(p)))
            } else if let Some(&s) = ctx.px.slots.get(n) {
                Ok(ctx
                    .slot_vals
                    .get(&s)
                    .copied()
                    .unwrap_or_else(|| arena.mk(DagNode::Slot(s))))
            } else if let Some(&d) = ctx.px.derives.get(n) {
                Ok(arena.mk(DagNode::Derive(d)))
            } else if let Some(&r) = ctx.px.resources.get(n) {
                Ok(arena.mk(DagNode::Resource(r)))
            } else {
                Err(format!("unresolved `{n}` in Stage 2"))
            }
        }
        Expr::Unary(op, x, _) => {
            let v = eval_ast_expr(arena, ctx, x)?;
            Ok(arena.mk(DagNode::Unary(u8::from(matches!(op, UnOp::Not)), v)))
        }
        Expr::Binary(BinOp::And, a, b, _) => {
            let (va, vb, f) = (
                eval_ast_expr(arena, ctx, a)?,
                eval_ast_expr(arena, ctx, b)?,
                arena.mk(DagNode::Bool(false)),
            );
            Ok(arena.mk(DagNode::Ternary(va, vb, f)))
        }
        Expr::Binary(BinOp::Or, a, b, _) => {
            let (va, vb, t) = (
                eval_ast_expr(arena, ctx, a)?,
                eval_ast_expr(arena, ctx, b)?,
                arena.mk(DagNode::Bool(true)),
            );
            Ok(arena.mk(DagNode::Ternary(va, t, vb)))
        }
        Expr::Binary(op, a, b, _) => {
            let (va, vb) = (eval_ast_expr(arena, ctx, a)?, eval_ast_expr(arena, ctx, b)?);
            if *op == BinOp::Add && (ctx.is_str(arena, va) || ctx.is_str(arena, vb)) {
                return Ok(arena.mk(DagNode::Concat(va, vb)));
            }
            Ok(arena.mk(DagNode::Binary(
                bin_code(*op).ok_or("unsupported op")?,
                va,
                vb,
            )))
        }
        Expr::Ternary(c, t, e, _) => {
            let (vc, vt, ve) = (
                eval_ast_expr(arena, ctx, c)?,
                eval_ast_expr(arena, ctx, t)?,
                eval_ast_expr(arena, ctx, e)?,
            );
            Ok(arena.mk(DagNode::Ternary(vc, vt, ve)))
        }
        Expr::Template(parts, _) => {
            let mut acc: Option<NodeId> = None;
            for p in parts {
                let piece = match p {
                    TemplatePart::Text(s) => arena.mk(DagNode::Str(s.clone())),
                    TemplatePart::Expr(e) => {
                        let v = eval_ast_expr(arena, ctx, e)?;
                        arena.mk(DagNode::StdlibCall(Stdlib::ToString as u8, vec![v]))
                    }
                };
                acc = Some(acc.map_or(piece, |prev| arena.mk(DagNode::Concat(prev, piece))));
            }
            Ok(acc.unwrap_or_else(|| arena.mk(DagNode::Str(String::new()))))
        }
        Expr::Call(name, args, _) => {
            let f =
                Stdlib::from_name(name).ok_or_else(|| format!("call `{name}` outside Stage 2"))?;
            let vs = eval_ast_list(arena, ctx, args)?;
            Ok(arena.mk(DagNode::StdlibCall(f as u8, vs)))
        }
        Expr::List(xs, _) => {
            let vs = eval_ast_list(arena, ctx, xs)?;
            Ok(arena.mk(DagNode::List(vs)))
        }
        _ => Err("expr outside Stage 2".into()),
    }
}

enum VmOp {
    Push(DagNode),
    Some,
    LoadSlot(u32),
    Field(u16),
    Record(u32),
    List(u32),
    Bin(u8),
    Concat,
    Un(u8),
    Jump(u32),
    Jif(u32),
    Call(u8, usize),
    StoreSlot(u32),
    Command(String, u16),
    Pop,
    BindLocal,
    LoadLocal(u16),
    DropLocal,
    Return,
    Send(u32, String, u16),
    Refresh(u32),
}

struct Instr {
    pc: usize,
    op: VmOp,
}

fn dec<T, E: std::fmt::Debug>(r: Result<T, E>) -> Result<T, String> {
    r.map_err(|e| format!("{e:?}"))
}

fn decode_bytecode(plan: &Plan, code: Code) -> Result<Vec<Instr>, String> {
    let (bytes, mut out) = (plan.code(code), Vec::new());
    let mut r = Reader::new(bytes);
    while !r.is_empty() {
        let pc = bytes.len() - r.remaining();
        let raw = dec(r.u8())?;
        let op = Opcode::from_wire(raw).ok_or_else(|| format!("bad opcode 0x{raw:02x}"))?;
        let decoded = match op {
            Opcode::Number => VmOp::Push(DagNode::Number(dec(r.f64())?.to_bits())),
            Opcode::Bool => VmOp::Push(DagNode::Bool(dec(r.u8())? != 0)),
            Opcode::Str => VmOp::Push(DagNode::Str(plan.str(StrId(dec(r.u32())?)).into())),
            Opcode::None => VmOp::Push(DagNode::None),
            Opcode::Unit => VmOp::Push(DagNode::Unit),
            Opcode::LoadDerive => VmOp::Push(DagNode::Derive(dec(r.u32())?)),
            Opcode::LoadResource => VmOp::Push(DagNode::Resource(dec(r.u32())?)),
            Opcode::LoadParam => VmOp::Push(DagNode::Param(dec(r.u16())?)),
            Opcode::Some => VmOp::Some,
            Opcode::LoadSlot => VmOp::LoadSlot(dec(r.u32())?),
            Opcode::Field => VmOp::Field(dec(r.u16())?),
            Opcode::Record => VmOp::Record(dec(r.u32())?),
            Opcode::List => VmOp::List(dec(r.u32())?),
            Opcode::Add => VmOp::Bin(0),
            Opcode::Sub => VmOp::Bin(1),
            Opcode::Mul => VmOp::Bin(2),
            Opcode::Div => VmOp::Bin(3),
            Opcode::Rem => VmOp::Bin(4),
            Opcode::Eq => VmOp::Bin(5),
            Opcode::Ne => VmOp::Bin(6),
            Opcode::Lt => VmOp::Bin(7),
            Opcode::Le => VmOp::Bin(8),
            Opcode::Gt => VmOp::Bin(9),
            Opcode::Ge => VmOp::Bin(10),
            Opcode::Concat => VmOp::Concat,
            Opcode::Neg => VmOp::Un(0),
            Opcode::Not => VmOp::Un(1),
            Opcode::Jump => VmOp::Jump(dec(r.u32())?),
            Opcode::JumpIfFalse => VmOp::Jif(dec(r.u32())?),
            Opcode::Call => {
                let id = dec(r.u8())?;
                VmOp::Call(id, Stdlib::from_wire(id).ok_or("bad stdlib")?.arity())
            }
            Opcode::StoreSlot => VmOp::StoreSlot(dec(r.u32())?),
            Opcode::Command => VmOp::Command(plan.str(StrId(dec(r.u32())?)).into(), dec(r.u16())?),
            Opcode::Pop => VmOp::Pop,
            Opcode::BindLocal => VmOp::BindLocal,
            Opcode::LoadLocal => VmOp::LoadLocal(dec(r.u16())?),
            Opcode::DropLocal => VmOp::DropLocal,
            Opcode::Return => VmOp::Return,
            Opcode::Send => VmOp::Send(
                dec(r.u32())?,
                plan.str(StrId(dec(r.u32())?)).into(),
                dec(r.u16())?,
            ),
            Opcode::Refresh => VmOp::Refresh(dec(r.u32())?),
            other => return Err(format!("opcode `{other:?}` outside Stage 2")),
        };
        out.push(Instr { pc, op: decoded });
    }
    Ok(out)
}

#[derive(Clone, Default)]
struct VmState {
    stack: Vec<NodeId>,
    locals: Vec<NodeId>,
    writes: BTreeMap<u32, NodeId>,
    writes_mask: BTreeMap<u32, NodeId>,
    effects: Vec<(NodeId, EffectObs)>,
    allowlist_ok: bool,
    post_store_load_ok: bool,
}

impl VmState {
    fn pop(&mut self) -> Result<NodeId, String> {
        self.stack.pop().ok_or_else(|| "underflow".into())
    }
    fn pop_n(&mut self, n: usize) -> Result<Vec<NodeId>, String> {
        let at = self.stack.len().checked_sub(n).ok_or("underflow")?;
        Ok(self.stack.split_off(at))
    }
    fn push_mk(&mut self, arena: &mut DagArena, node: DagNode) {
        self.stack.push(arena.mk(node));
    }
}

struct VmCtx<'a> {
    plan: &'a Plan,
    instrs: &'a [Instr],
    pc_to_idx: BTreeMap<usize, usize>,
    declared: &'a BTreeSet<u32>,
}

fn eval_vm_body(
    arena: &mut DagArena,
    plan: &Plan,
    code: Code,
    declared: &BTreeSet<u32>,
) -> Result<BodyObs, String> {
    let instrs = decode_bytecode(plan, code)?;
    let vctx = VmCtx {
        plan,
        instrs: &instrs,
        pc_to_idx: instrs
            .iter()
            .enumerate()
            .map(|(i, ins)| (ins.pc, i))
            .collect(),
        declared,
    };
    let mut st = VmState {
        allowlist_ok: true,
        post_store_load_ok: true,
        ..VmState::default()
    };
    let t = arena.mk(DagNode::Bool(true));
    exec_range(arena, &vctx, 0, instrs.len(), t, &mut st)?;
    Ok(BodyObs {
        return_val: st.stack.pop().unwrap_or_else(|| arena.mk(DagNode::Unit)),
        writes: st.writes,
        writes_mask: st.writes_mask,
        effects: st.effects,
        write_allowlist_ok: st.allowlist_ok,
        post_store_load_ok: st.post_store_load_ok,
        instructions: instrs.len(),
        dag_nodes: arena.created,
    })
}

fn exec_range(
    arena: &mut DagArena,
    vc: &VmCtx<'_>,
    start: usize,
    end: usize,
    pc: NodeId,
    st: &mut VmState,
) -> Result<(), String> {
    let mut i = start;
    while i < end {
        match &vc.instrs[i].op {
            VmOp::Push(n) => st.push_mk(arena, n.clone()),
            VmOp::Some => {
                let v = st.pop()?;
                st.push_mk(arena, DagNode::Some(v));
            }
            VmOp::LoadSlot(s) => {
                // `Opcode::LoadSlot` always reads the pre-turn snapshot (`LLP 1228.001` D4.2).
                if st.writes_mask.contains_key(s) {
                    st.post_store_load_ok = false;
                }
                st.push_mk(arena, DagNode::Slot(*s));
            }
            VmOp::Field(f) => {
                let v = st.pop()?;
                st.push_mk(arena, DagNode::Field(v, *f));
            }
            VmOp::Record(t) => {
                let fs = st.pop_n(vc.plan.types[*t as usize].fields.len as usize)?;
                st.push_mk(arena, DagNode::Record(*t, fs));
            }
            VmOp::List(n) => {
                let xs = st.pop_n(*n as usize)?;
                st.push_mk(arena, DagNode::List(xs));
            }
            VmOp::Bin(tag) => {
                let (b, a) = (st.pop()?, st.pop()?);
                st.push_mk(arena, DagNode::Binary(*tag, a, b));
            }
            VmOp::Concat => {
                let (b, a) = (st.pop()?, st.pop()?);
                st.push_mk(arena, DagNode::Concat(a, b));
            }
            VmOp::Un(tag) => {
                let a = st.pop()?;
                st.push_mk(arena, DagNode::Unary(*tag, a));
            }
            VmOp::Call(id, arity) => {
                let args = st.pop_n(*arity)?;
                st.push_mk(arena, DagNode::StdlibCall(*id, args));
            }
            VmOp::StoreSlot(s) => {
                let v = st.pop()?;
                st.allowlist_ok &= vc.declared.is_empty() || vc.declared.contains(s);
                st.writes.insert(*s, v);
                st.writes_mask.insert(*s, arena.mk(DagNode::Bool(true)));
            }
            VmOp::Command(name, argc) => {
                let vs = st.pop_n(*argc as usize)?;
                st.effects.push((pc, EffectObs::Command(name.clone(), vs)));
            }
            VmOp::Send(m, src, argc) => {
                let vs = st.pop_n(*argc as usize)?;
                st.effects.push((pc, EffectObs::Send(*m, src.clone(), vs)));
            }
            VmOp::Refresh(r) => st.effects.push((pc, EffectObs::Refresh(*r))),
            VmOp::Pop => {
                st.pop()?;
            }
            VmOp::BindLocal => {
                let v = st.pop()?;
                st.locals.push(v);
            }
            VmOp::LoadLocal(idx) => st
                .stack
                .push(*st.locals.get(*idx as usize).ok_or("bad local")?),
            VmOp::DropLocal => {
                st.locals.pop().ok_or("drop local")?;
            }
            VmOp::Return => break,
            VmOp::Jump(target) => {
                let &tidx = vc.pc_to_idx.get(&(*target as usize)).ok_or("bad jump")?;
                if tidx <= i {
                    return Err("backward jump outside Stage 2".into());
                }
                i = tidx;
                continue;
            }
            VmOp::Jif(else_pc) => {
                let cond = st.pop()?;
                let &else_idx = vc.pc_to_idx.get(&(*else_pc as usize)).ok_or("bad jif")?;
                if else_idx <= i || else_idx > end {
                    return Err("non-structured branch".into());
                }
                let (then_end, join_idx) = match else_idx
                    .checked_sub(1)
                    .filter(|&k| k > i)
                    .and_then(|k| match vc.instrs[k].op {
                        VmOp::Jump(jpc) => Some((k, jpc)),
                        _ => None,
                    }) {
                    Some((k, jpc)) => {
                        let &jidx = vc.pc_to_idx.get(&(jpc as usize)).ok_or("bad join")?;
                        if jidx < else_idx || jidx > end {
                            return Err("non-structured join".into());
                        }
                        (k, jidx)
                    }
                    None => (else_idx, else_idx),
                };
                let (mut st_t, mut st_e) = (st.clone(), st.clone());
                st_t.effects.clear();
                st_e.effects.clear();
                let (tc, nc) = (arena.mk_and(pc, cond), arena.mk_not(cond));
                let ec = arena.mk_and(pc, nc);
                exec_range(arena, vc, i + 1, then_end, tc, &mut st_t)?;
                exec_range(arena, vc, else_idx, join_idx, ec, &mut st_e)?;
                if st_t.stack.len() != st_e.stack.len() {
                    return Err("stack height mismatch".into());
                }
                st.stack = st_t
                    .stack
                    .iter()
                    .zip(&st_e.stack)
                    .map(|(&a, &b)| arena.mk_ternary(cond, a, b))
                    .collect();
                st.writes = arena.merge_writes(cond, &st.writes, &st_t.writes, &st_e.writes);
                st.writes_mask = arena.merge_writes_mask(
                    cond,
                    &st.writes_mask,
                    &st_t.writes_mask,
                    &st_e.writes_mask,
                );
                st.effects.extend(st_t.effects);
                st.effects.extend(st_e.effects);
                st.allowlist_ok &= st_t.allowlist_ok && st_e.allowlist_ok;
                st.post_store_load_ok &= st_t.post_store_load_ok && st_e.post_store_load_ok;
                i = join_idx;
                continue;
            }
        }
        i += 1;
    }
    Ok(())
}
