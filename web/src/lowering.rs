//! Standalone expressions over kept scalar slots. The web expression table
//! supplies the forms and helper definitions (LLP 1177.009).
use crate::{
    expr::{self, Disposition, Helpers},
    plan::Plan,
};
use exact_plan::cfg_fold::{fold, CfgBlock, CfgExpr, CfgExprKind, CfgStmtKind};
use exact_plan::{Code, Opcode, Stdlib, TypeKind, Value};
use exact_runner::machine::Instruction;
use std::{collections::BTreeSet, rc::Rc};

type Args = Vec<Rc<Expr>>;
type Checked<T> = Result<T, String>;

#[derive(Clone, PartialEq)]
pub(crate) enum Expr {
    Number(f64),
    Text(String),
    Bool(bool),
    Slot(u32),
    Op(Opcode, Args),
    Function(Stdlib, Args),
    Choose(Rc<Expr>, Rc<Expr>, Rc<Expr>),
    Option(Option<Rc<Expr>>),
    All(Args),
    Fits(Args),
    CheckedConcat(Args),
    Temporary(usize, Rc<Expr>),
    List(Args),
    Parameter(Rc<Expr>, bool),
    Input,
    Unit,
}

impl Expr {
    fn visit(&self, visit: &mut impl FnMut(&Self)) {
        visit(self);
        match self {
            Self::Op(_, args)
            | Self::Function(_, args)
            | Self::All(args)
            | Self::Fits(args)
            | Self::CheckedConcat(args)
            | Self::List(args) => {
                args.iter().for_each(|arg| arg.visit(visit));
            }
            Self::Choose(test, yes, no) => {
                test.visit(visit);
                yes.visit(visit);
                no.visit(visit);
            }
            Self::Option(Some(value)) => value.visit(visit),
            _ => {}
        }
    }

    pub fn slots(&self, into: &mut BTreeSet<u32>) {
        self.visit(&mut |expr| {
            if let Self::Slot(id) = expr {
                into.insert(*id);
            }
        });
    }

    pub fn helpers(&self, into: &mut Helpers) {
        self.visit(&mut |expr| {
            match expr {
                Self::Fits(_) => *into = into.with(expr::Helper::StringExtent),
                Self::CheckedConcat(_) => *into = into.with(expr::Helper::CheckedConcat),
                _ => {}
            }
            if let Self::Function(f, _) = expr {
                if let Some(helper) = expr::function_helper(*f) {
                    *into = into.with(helper);
                }
            }
        });
    }

    pub fn arithmetic(&self) -> bool {
        match self {
            Self::Op(Opcode::Add | Opcode::Sub | Opcode::Mul | Opcode::Div | Opcode::Rem, _) => {
                true
            }
            Self::Op(_, args) | Self::Function(_, args) => args.iter().any(|arg| arg.arithmetic()),
            Self::Choose(_, yes, no) => yes.arithmetic() || no.arithmetic(),
            Self::Option(Some(value))
            | Self::Temporary(_, value)
            | Self::Parameter(value, false) => value.arithmetic(),
            _ => false,
        }
    }

    pub fn finite_by_construction(&self) -> bool {
        // These bounds apply to every finite operand, including f64::MAX.
        let bounded =
            |value: &Expr, limit: f64| matches!(value, Self::Number(n) if n.abs() <= limit);
        match self {
            Self::Number(_) | Self::Slot(_) | Self::Option(None) | Self::Parameter(_, true) => true,
            Self::Temporary(_, value)
            | Self::Parameter(value, false)
            | Self::Option(Some(value)) => value.finite_by_construction(),
            Self::Choose(_, a, b) => a.finite_by_construction() && b.finite_by_construction(),
            Self::Op(Opcode::Neg, args) => args[0].finite_by_construction(),
            Self::Op(Opcode::Div | Opcode::Rem, args) => {
                matches!(&*args[1], Self::Number(n) if n.abs() >= 1.)
                    && args[0].finite_by_construction()
            }
            Self::Op(op @ (Opcode::Add | Opcode::Sub | Opcode::Mul), args) => {
                let limit = if *op == Opcode::Mul {
                    1.
                } else {
                    f64::from(u32::MAX)
                };
                args.iter().any(|v| bounded(v, limit))
                    && args.iter().all(|v| v.finite_by_construction())
            }
            Self::Function(
                Stdlib::Length
                | Stdlib::IndexOf
                | Stdlib::Scalars
                | Stdlib::Utf16Length
                | Stdlib::ListLength,
                _,
            ) => true,
            _ => false,
        }
    }

    fn extent_check(&self) -> Option<Rc<Self>> {
        match self {
            Self::Op(_, args) | Self::Function(_, args) => {
                let mut checks = args
                    .iter()
                    .filter_map(|arg| arg.extent_check())
                    .collect::<Args>();
                if matches!(self, Self::Op(Opcode::Concat, _)) {
                    checks.push(Rc::new(Self::Fits(args.clone())));
                }
                all(checks)
            }
            Self::Choose(test, yes, no) => all(test
                .extent_check()
                .into_iter()
                .chain(branch_check(test, yes.extent_check(), no.extent_check()))
                .collect()),
            Self::Option(Some(value)) => value.extent_check(),
            _ => None,
        }
    }

    fn text_bound(&self) -> Option<usize> {
        match self {
            Self::Text(value) => Some(value.len()),
            Self::Temporary(_, value) => value.text_bound(),
            Self::Choose(_, yes, no) => Some(yes.text_bound()?.max(no.text_bound()?)),
            Self::Op(Opcode::Concat, args) => {
                args[0].text_bound()?.checked_add(args[1].text_bound()?)
            }
            _ => None,
        }
    }

    fn option(&self) -> bool {
        match self {
            Self::Option(_) => true,
            Self::Temporary(_, value) | Self::Parameter(value, _) => value.option(),
            Self::Choose(_, yes, no) => yes.option() || no.option(),
            _ => false,
        }
    }

    fn known_value(&self) -> Option<Value> {
        match self {
            Self::Number(value) => Some(Value::Number(*value)),
            Self::Text(value) => Some(Value::str(value)),
            Self::Bool(value) => Some(Value::Bool(*value)),
            _ => None,
        }
    }

    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::Number(value) | Value::Float(value) if value.is_finite() => {
                Some(Self::Number(if value == 0.0 { 0.0 } else { value }))
            }
            Value::Int(value) => Some(Self::Number(value as f64)),
            Value::Bool(value) => Some(Self::Bool(value)),
            value => value.as_str().map(|text| Self::Text(text.into())),
        }
    }

    pub fn js(&self) -> String {
        self.js_at(&BTreeSet::new())
    }

    pub fn js_at(&self, proposed: &BTreeSet<u32>) -> String {
        let js = |expr: &Rc<Self>| expr.js_at(proposed);
        match self {
            Self::Number(n) => n.to_string(),
            Self::Text(s) => crate::resource::quote(s),
            Self::Bool(value) => value.to_string(),
            Self::Slot(id) => format!("{}{id}", if proposed.contains(id) { "v" } else { "s" }),
            Self::Input => crate::control_emission::PAYLOAD.into(),
            Self::Unit => "undefined".into(),
            Self::Option(None) => "null".into(),
            Self::Option(Some(value)) => js(value),
            Self::All(checks) => {
                format!("({})", checks.iter().map(js).collect::<Vec<_>>().join("&&"))
            }
            Self::Fits(args) => expr::concat_fits(&js(&args[0]), &js(&args[1])),
            Self::CheckedConcat(args) => expr::checked_concat(&js(&args[0]), &js(&args[1])),
            Self::Temporary(pc, _) => format!("c{pc}"),
            Self::List(args) => format!("[{}]", args.iter().map(js).collect::<Vec<_>>().join(",")),
            Self::Parameter(..) => "p0".into(),
            Self::Op(op, args) => {
                let mut operands = args.iter().map(js).collect::<Vec<_>>();
                if matches!(op, Opcode::Neg | Opcode::Sub)
                    && matches!(&**args.last().unwrap(), Self::Number(n) if n.is_sign_negative())
                {
                    let last = operands.last_mut().unwrap();
                    *last = format!("({last})");
                }
                expr::primitive(*op, &operands, true)
            }
            Self::Function(f, args) => {
                let Disposition::Lowered(form) = expr::function(*f) else {
                    unreachable!("admitted standard function {f:?}");
                };
                expr::print(form, &args.iter().map(js).collect::<Vec<_>>())
            }
            Self::Choose(test, yes, no) => {
                // Contract's short-circuit operators keep the first operand
                // in the other arm. Its outcome is already known there.
                let other = if Rc::ptr_eq(test, no) {
                    "false".into()
                } else if matches!(&**test, Self::Op(Opcode::Not, args) if Rc::ptr_eq(&args[0], no))
                {
                    "true".into()
                } else {
                    js(no)
                };
                expr::conditional(&js(test), &js(yes), &other)
            }
        }
    }
}

fn all(mut checks: Args) -> Option<Rc<Expr>> {
    match checks.len() {
        0 => None,
        1 => checks.pop(),
        _ => Some(Rc::new(Expr::All(checks))),
    }
}

fn branch_check(test: &Rc<Expr>, yes: Option<Rc<Expr>>, no: Option<Rc<Expr>>) -> Option<Rc<Expr>> {
    if yes.is_none() && no.is_none() {
        return None;
    }
    let pass = || Rc::new(Expr::Bool(true));
    Some(Rc::new(Expr::Choose(
        test.clone(),
        yes.unwrap_or_else(pass),
        no.unwrap_or_else(pass),
    )))
}

// Materialize a value that can refuse or has effects once, at its bytecode
// instruction, in a turn-scoped temporary. Fold only pure, total, single-use
// values into consumers. Each arm assigns the same temporary for a merged local.
#[derive(Clone)]
pub(crate) enum Stage {
    Value(usize, Expr),
    Write(usize),
    Branch(Rc<Expr>, Vec<Self>, Vec<Self>),
}

impl Stage {
    pub(crate) fn dependencies(&self, slots: &mut BTreeSet<u32>) {
        match self {
            Self::Value(_, value) => value.slots(slots),
            Self::Write(_) => {}
            Self::Branch(test, yes, no) => {
                test.slots(slots);
                for stage in yes.iter().chain(no) {
                    stage.dependencies(slots);
                }
            }
        }
    }

    pub(crate) fn emit(
        &self,
        out: &mut String,
        helpers: &mut Helpers,
        writes: &[(u32, Expr)],
        temps: &[String],
        proposed: &BTreeSet<u32>,
    ) {
        match self {
            Self::Value(pc, value) => {
                value.helpers(helpers);
                out.push_str(&format!("var c{pc}={};", value.js_at(proposed)));
            }
            Self::Write(index) => {
                out.push_str(&format!("var {}={};", temps[*index], writes[*index].1.js()));
            }
            Self::Branch(test, yes, no) => {
                test.helpers(helpers);
                out.push_str(&format!("if({}){{", test.js_at(proposed)));
                for stage in yes {
                    stage.emit(out, helpers, writes, temps, proposed);
                }
                if !no.is_empty() {
                    out.push_str("}else{");
                    for stage in no {
                        stage.emit(out, helpers, writes, temps, proposed);
                    }
                }
                out.push('}');
            }
        }
    }
}

pub(crate) struct Body {
    pub value: Expr,
    pub writes: Vec<(u32, Expr)>,
    pub checks: Args,
    pub staging: Vec<Stage>,
    pub temporaries: Vec<usize>,
}

pub(crate) fn lower(plan: &Plan, code: Code) -> Checked<Body> {
    lower_at(plan, code, &[], 0, false, &mut BTreeSet::new())
}

pub(crate) fn parameters(plan: &Plan, code: Code, args: &[Expr]) -> Checked<Body> {
    lower_at(
        plan,
        code,
        args,
        0,
        plan.router.is_none(),
        &mut BTreeSet::new(),
    )
}

fn scalar_slot(plan: &Plan, id: u32) -> bool {
    let slot = &plan.slots[id as usize];
    !slot.persist
        && matches!(
            plan.type_(slot.ty).kind,
            TypeKind::Number | TypeKind::Int | TypeKind::Float | TypeKind::String | TypeKind::Bool
        )
}

fn callable(f: Stdlib) -> bool {
    matches!(
        f,
        Stdlib::ToString
            | Stdlib::Trim
            | Stdlib::Length
            | Stdlib::Scalars
            | Stdlib::Utf16Length
            | Stdlib::ListLength
            | Stdlib::IndexOf
            | Stdlib::Slice
            | Stdlib::Includes
    ) && matches!(expr::function(f), Disposition::Lowered(_))
}

pub(crate) fn extended(plan: &Plan, code: Code) -> bool {
    crate::active::walk(plan, vec![code])
        .iter()
        .any(|i| match i.op {
            Opcode::Call => i.args[0] != Stdlib::ToString as u64,
            Opcode::Bool
            | Opcode::Eq
            | Opcode::Ne
            | Opcode::Lt
            | Opcode::Le
            | Opcode::Gt
            | Opcode::Ge
            | Opcode::Not
            | Opcode::JumpIfFalse
            | Opcode::Some
            | Opcode::None => true,
            _ => false,
        })
}

fn known_refusal(plan: &Plan, i: &Instruction) -> Option<String> {
    match i.op {
        Opcode::Number if !i.number.is_finite() => Some("nonfinite literal".into()),
        Opcode::LoadSlot | Opcode::StoreSlot if !scalar_slot(plan, i.args[0] as u32) => {
            Some("non-scalar or persisted active state".into())
        }
        Opcode::Call => {
            let f = Stdlib::from_wire(i.args[0] as u8)?;
            (!callable(f)).then(|| format!("Call lowering ({f:?})"))
        }
        Opcode::Number
        | Opcode::Int
        | Opcode::FloatToInt
        | Opcode::Str
        | Opcode::Bool
        | Opcode::Unit
        | Opcode::None
        | Opcode::Some
        | Opcode::LoadSlot
        | Opcode::LoadParam
        | Opcode::LoadDerive
        | Opcode::StoreSlot
        | Opcode::BindLocal
        | Opcode::LoadLocal
        | Opcode::DropLocal
        | Opcode::Jump
        | Opcode::JumpIfFalse
        | Opcode::Return => None,
        op if expr::primitive_arity(op).is_some() => None,
        op => Some(format!("{op:?} lowering")),
    }
}

// Decode independently of the first failure to construct a value. A refused
// expression never contributes to the script.
pub(crate) fn refusals(plan: &Plan, code: Code, first: String) -> String {
    let mut reasons = BTreeSet::from([first]);
    reasons.extend(
        crate::active::walk(plan, vec![code])
            .iter()
            .filter_map(|i| known_refusal(plan, i)),
    );
    reasons.into_iter().collect::<Vec<_>>().join("; ")
}

#[derive(Clone, Default)]
struct LowerState {
    locals: Args,
    checks: Args,
    staging: Vec<Stage>,
    writes: Vec<(u32, Expr)>,
}

fn temporary(used: &mut BTreeSet<usize>, mut pc: usize) -> usize {
    while !used.insert(pc) {
        pc += 1;
    }
    pc
}

fn call(plan: &Plan, f: Stdlib, args: Args) -> Expr {
    // Keep the existing standalone spelling for scalar string conversion.
    if f != Stdlib::ToString {
        let constant = args
            .iter()
            .map(|arg| arg.known_value())
            .collect::<Option<Vec<_>>>();
        if let Some(value) = constant
            .and_then(|values| expr::fold_function(plan, f, &values))
            .and_then(Expr::from_value)
        {
            return value;
        }
    }
    Expr::Function(f, args)
}

#[allow(clippy::too_many_arguments)]
fn lower_block(
    plan: &Plan,
    block: &CfgBlock,
    args: &[Expr],
    depth: usize,
    checked: bool,
    in_branch: bool,
    used: &mut BTreeSet<usize>,
    st: &mut LowerState,
) -> Checked<Option<Rc<Expr>>> {
    if block.aborted {
        return Err("AbortTurn lowering".into());
    }
    let routed = plan.router.is_some();
    for stmt in &block.stmts {
        match &stmt.kind {
            CfgStmtKind::BindLocal(_, _, value) => {
                let v = lower_expr(plan, value, args, depth, checked, in_branch, used, st)?;
                if routed {
                    st.checks.extend(v.extent_check());
                }
                st.locals.push(v);
            }
            CfgStmtKind::DropLocal(_) => {
                st.locals.pop().ok_or("unbound local")?;
            }
            CfgStmtKind::StoreSlot(id, value) => {
                if !scalar_slot(plan, id.0) {
                    return Err("non-scalar or persisted active state".into());
                }
                if in_branch {
                    return Err("StoreSlot lowering (write inside a conditional arm)".into());
                }
                let v = lower_expr(plan, value, args, depth, checked, in_branch, used, st)?;
                if checked {
                    st.staging.push(Stage::Write(st.writes.len()));
                }
                st.writes.push((id.0, (*v).clone()));
            }
            CfgStmtKind::StoreLocal(..) => return Err("StoreLocal lowering".into()),
            CfgStmtKind::StoreSessionSlot(..) => return Err("StoreSessionSlot lowering".into()),
            CfgStmtKind::Emit(..) => return Err("Emit lowering".into()),
            CfgStmtKind::Send(..) => return Err("Send lowering".into()),
            CfgStmtKind::Command(..) => return Err("Command lowering".into()),
            CfgStmtKind::Refresh(..) => return Err("Refresh lowering".into()),
            CfgStmtKind::Pop(_) => return Err("Pop lowering".into()),
            CfgStmtKind::If(..) | CfgStmtKind::IfElse(..) => {
                return Err("JumpIfFalse lowering".into());
            }
            CfgStmtKind::IfSome(..) => return Err("JumpIfNone lowering".into()),
        }
    }
    match &block.result {
        Some(expr) => Ok(Some(lower_expr(
            plan, expr, args, depth, checked, in_branch, used, st,
        )?)),
        None => Ok(None),
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_expr(
    plan: &Plan,
    expr: &CfgExpr,
    args: &[Expr],
    depth: usize,
    checked: bool,
    in_branch: bool,
    used: &mut BTreeSet<usize>,
    st: &mut LowerState,
) -> Checked<Rc<Expr>> {
    let routed = plan.router.is_some();
    let value = match &expr.kind {
        CfgExprKind::Number(n) => {
            if !n.is_finite() {
                return Err("nonfinite literal".into());
            }
            Expr::Number(*n)
        }
        CfgExprKind::Str(id) => Expr::Text(plan.str(*id).into()),
        CfgExprKind::Bool(b) => Expr::Bool(*b),
        CfgExprKind::Unit => Expr::Unit,
        CfgExprKind::None => Expr::Option(None),
        CfgExprKind::Some(inner) => {
            let v = lower_expr(plan, inner, args, depth, checked, in_branch, used, st)?;
            if v.option() {
                return Err("Some lowering (nested option)".into());
            }
            Expr::Option(Some(v))
        }
        CfgExprKind::LoadSlot(id) => {
            if !scalar_slot(plan, id.0) {
                return Err("non-scalar or persisted active state".into());
            }
            Expr::Slot(id.0)
        }
        CfgExprKind::LoadParam(i) => args
            .get(*i as usize)
            .cloned()
            .ok_or("unbound action parameter")?,
        CfgExprKind::LoadDerive(id) => {
            let derive = &plan.derives[id.0 as usize];
            let body = lower_at(plan, derive.body, args, depth + 1, checked, used)?;
            if !body.writes.is_empty() {
                return Err("derive writes state".into());
            }
            st.checks.extend(body.checks);
            st.staging.extend(body.staging);
            body.value
        }
        CfgExprKind::LoadLocal(_, slot) => {
            return st
                .locals
                .get(*slot as usize)
                .cloned()
                .ok_or_else(|| "unbound local".into());
        }
        CfgExprKind::Let(_, _, bound, body) => {
            let v = lower_expr(plan, bound, args, depth, checked, in_branch, used, st)?;
            if routed {
                st.checks.extend(v.extent_check());
            }
            st.locals.push(v);
            let res = lower_block(plan, body, args, depth, checked, in_branch, used, st)?;
            st.locals.pop().ok_or("unbound local")?;
            return res.ok_or_else(|| "one expression result required".into());
        }
        CfgExprKind::IfElse(cond, then_b, else_b) => {
            let test = lower_expr(plan, cond, args, depth, checked, in_branch, used, st)?;
            let check_base = st.checks.len();
            let stage_base = st.staging.len();
            let saved_locals = st.locals.clone();
            let yes = lower_block(plan, then_b, args, depth, checked, true, used, st)?
                .ok_or("conditional arms need equal stack and local shapes")?;
            let yes_checks = all(st.checks.split_off(check_base));
            let mut yes_stages = st.staging.split_off(stage_base);
            st.locals = saved_locals;
            let no = lower_block(plan, else_b, args, depth, checked, true, used, st)?
                .ok_or("conditional arms need equal stack and local shapes")?;
            let no_checks = all(st.checks.split_off(check_base));
            let mut no_stages = st.staging.split_off(stage_base);
            st.checks.extend(branch_check(&test, yes_checks, no_checks));
            let staged = !yes_stages.is_empty() || !no_stages.is_empty();
            let out = if Rc::ptr_eq(&yes, &no) {
                no
            } else {
                let choice = Rc::new(Expr::Choose(test.clone(), yes.clone(), no.clone()));
                if staged {
                    let id = temporary(used, expr.pc);
                    yes_stages.push(Stage::Value(id, (*yes).clone()));
                    no_stages.push(Stage::Value(id, (*no).clone()));
                    Rc::new(Expr::Temporary(id, choice))
                } else {
                    choice
                }
            };
            if staged {
                st.staging.push(Stage::Branch(test, yes_stages, no_stages));
            }
            return Ok(out);
        }
        CfgExprKind::Call(f, call_args) => {
            if !callable(*f) {
                return Err(format!("Call lowering ({f:?})"));
            }
            let mut lowered = Vec::with_capacity(call_args.len());
            for (idx, a) in call_args.iter().enumerate() {
                if checked
                    && *f == Stdlib::Length
                    && idx == 0
                    && matches!(&a.kind, CfgExprKind::List(items) if items.len() == 1)
                {
                    let CfgExprKind::List(items) = &a.kind else {
                        unreachable!()
                    };
                    let item =
                        lower_expr(plan, &items[0], args, depth, checked, in_branch, used, st)?;
                    lowered.push(Rc::new(Expr::List(vec![item])));
                } else {
                    lowered.push(lower_expr(
                        plan, a, args, depth, checked, in_branch, used, st,
                    )?);
                }
            }
            call(plan, *f, lowered)
        }
        CfgExprKind::Unary(op, arg) => {
            if expr::primitive_arity(*op).is_none() {
                return Err(format!("{op:?} lowering"));
            }
            if *op == Opcode::I53Neg {
                crate::expr::Helper::I53.require(plan);
            }
            let v = lower_expr(plan, arg, args, depth, checked, in_branch, used, st)?;
            Expr::Op(*op, vec![v])
        }
        CfgExprKind::Binary(op, lhs, rhs) => {
            if expr::primitive_arity(*op).is_none() {
                return Err(format!("{op:?} lowering"));
            }
            if matches!(
                op,
                Opcode::I53Add | Opcode::I53Sub | Opcode::I53Mul | Opcode::I53Div | Opcode::I53Rem
            ) {
                crate::expr::Helper::I53.require(plan);
            }
            let lv = lower_expr(plan, lhs, args, depth, checked, in_branch, used, st)?;
            let rv = lower_expr(plan, rhs, args, depth, checked, in_branch, used, st)?;
            let pair = vec![lv, rv];
            let bounded = *op == Opcode::Concat && {
                pair[0]
                    .text_bound()
                    .zip(pair[1].text_bound())
                    .and_then(|(a, b)| a.checked_add(b))
                    .is_some_and(|bytes| bytes <= exact_plan::strings::MAX_STRING)
            };
            let value = if *op == Opcode::Concat && checked && !bounded {
                Expr::CheckedConcat(pair)
            } else {
                if *op == Opcode::Concat && !routed && !checked && !bounded {
                    st.checks.push(Rc::new(Expr::Fits(pair.clone())));
                }
                Expr::Op(*op, pair)
            };
            if matches!(value, Expr::CheckedConcat(_))
                || checked && matches!(op, Opcode::Div | Opcode::Rem)
            {
                let id = temporary(used, expr.pc);
                st.staging.push(Stage::Value(id, value.clone()));
                Expr::Temporary(id, Rc::new(value))
            } else {
                value
            }
        }
        CfgExprKind::WithTail(inner, tail) => {
            let v = lower_expr(plan, inner, args, depth, checked, in_branch, used, st)?;
            let tail_block = CfgBlock {
                stmts: tail.clone(),
                result: None,
                aborted: false,
            };
            lower_block(plan, &tail_block, args, depth, checked, in_branch, used, st)?;
            return Ok(v);
        }
        CfgExprKind::List(_) => return Err("List lowering".into()),
        CfgExprKind::Record(..) => return Err("Record lowering".into()),
        CfgExprKind::Field(..) => return Err("Field lowering".into()),
        CfgExprKind::LoadResource(_) | CfgExprKind::LoadResourceCurrent(_) => {
            return Err("LoadResource lowering".into())
        }
        CfgExprKind::LoadItem(_) => return Err("LoadItem lowering".into()),
        CfgExprKind::LoadIndex(_) => return Err("LoadIndex lowering".into()),
        CfgExprKind::LoadBound(_) => return Err("LoadBound lowering".into()),
        CfgExprKind::ResourceStatus(op, _) | CfgExprKind::MutationStatus(op, _) => {
            return Err(format!("{op:?} lowering"));
        }
        CfgExprKind::ResourcePhase(..)
        | CfgExprKind::MutationPhase(..)
        | CfgExprKind::MutationPhaseKeyed(..) => return Err("AsyncPhase lowering".into()),
        CfgExprKind::StringScalarCompare(..) => return Err("StringScalarCompare lowering".into()),
        CfgExprKind::CollectionStatus(_) => return Err("CollectionStatus lowering".into()),
        CfgExprKind::LoadEnv(_) => return Err("LoadEnv lowering".into()),
        CfgExprKind::CollectionWrite(..) => return Err("CollectionWrite lowering".into()),
        CfgExprKind::Unwrap(_) | CfgExprKind::UnwrappedValue => {
            return Err("Unwrap lowering".into());
        }
        CfgExprKind::NativeProps(_) => return Err("NativeProps lowering".into()),
        CfgExprKind::IfSome(..) => return Err("JumpIfNone lowering".into()),
        CfgExprKind::Int(n) => Expr::Number(*n as f64),
        CfgExprKind::LoadSessionSlot(_) => return Err("LoadSessionSlot lowering".into()),
        CfgExprKind::FloatToInt(0, inner)
            if matches!(inner.kind, CfgExprKind::Call(Stdlib::IndexOf, _)) =>
        {
            return lower_expr(plan, inner, args, depth, checked, in_branch, used, st);
        }
        CfgExprKind::FloatToInt(..) => return Err("FloatToInt lowering".into()),
        CfgExprKind::Callback(op, ..) => return Err(format!("{op:?} lowering")),
    };
    Ok(Rc::new(value))
}

fn lower_at(
    plan: &Plan,
    code: Code,
    args: &[Expr],
    depth: usize,
    checked: bool,
    used: &mut BTreeSet<usize>,
) -> Checked<Body> {
    if depth > 32 {
        return Err("derive depth above 32".into());
    }
    let folded = fold(plan, code)
        .map_err(|e| format!("non-SCNF bytecode refused by single-path web lowerer: {e:?}"))?;
    let mut st = LowerState::default();
    let result = lower_block(
        plan,
        &folded.block,
        args,
        depth,
        checked,
        false,
        used,
        &mut st,
    )?;
    let value = match result {
        Some(v) => (*v).clone(),
        None if !st.writes.is_empty() => Expr::Unit,
        None => return Err("one expression result required".into()),
    };
    Ok(Body {
        value,
        writes: st.writes,
        checks: st.checks,
        staging: st.staging,
        temporaries: used.iter().copied().collect(),
    })
}
