//! Binary64-safe VC extraction and symbolic discharge (`LLP 1196` D3b).
#![forbid(unsafe_code)]

use crate::farkas::{infer_bounds, solve_farkas};
use contract_certify_validator::{
    ArithOp, CertNode, Certificate, LinearIneq, SafeArithCheck, VarDomain, SAFE_INT_MAX,
    SAFE_INT_MIN,
};
use contract_syntax::{Action, BinOp, Component, Expr, Stmt, TypeExpr, UnOp};
use std::collections::{BTreeMap, BTreeSet};

pub type Res<T> = Result<T, String>;
pub type Env = BTreeMap<String, SymVal>;
#[derive(Clone, Copy)]
pub struct Meta<'a>(pub &'a str, pub &'a str, pub usize);
pub struct Budget(pub usize, pub usize);

#[derive(Clone, Debug, Default)]
pub struct LinForm(pub BTreeMap<String, i128>, pub i128);

impl LinForm {
    pub fn add_scaled(&self, o: &Self, sign: i128) -> Option<Self> {
        let mut out = self.clone();
        out.1 = out.1.checked_add(o.1.checked_mul(sign)?)?;
        for (k, v) in &o.0 {
            let e = out.0.entry(k.clone()).or_insert(0);
            *e = e.checked_add(v.checked_mul(sign)?)?;
        }
        out.0.retain(|_, v| *v != 0);
        Some(out)
    }
    pub fn cmp_ineq(&self, o: &Self, strict: bool) -> Option<LinearIneq> {
        let d = self.add_scaled(o, -1)?;
        let rhs = d.1.checked_neg()?.checked_sub(i128::from(strict))?;
        Some(LinearIneq {
            terms: d.0.into_iter().collect(),
            rhs,
        })
    }
}

const BAD_FNS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sqrt", "pow", "exp", "log", "log10",
    "floor", "ceil", "round", "sum", "map", "filter", "every", "reduce", "flatMap",
];

pub fn check_supported(expr: &Expr, vis: &mut usize) -> Res<()> {
    *vis += 1;
    match expr {
        Expr::Number(n, _)
            if !n.is_finite() || n.fract() != 0.0 || n.abs() > SAFE_INT_MAX as f64 =>
        {
            Err(format!("unsupported: non-integral `{n}`"))
        }
        Expr::Binary(BinOp::Div | BinOp::Rem, ..) => Err("unsupported: division/remainder".into()),
        Expr::Binary(BinOp::Mul, a, b, _) => {
            check_supported(a, vis)?;
            check_supported(b, vis)?;
            (const_int(a).is_some() || const_int(b).is_some())
                .then_some(())
                .ok_or_else(|| "unsupported: nonlinear `*`".into())
        }
        Expr::Call(n, _, _) if BAD_FNS.contains(&n.as_str()) => Err(format!("unsupported: `{n}`")),
        Expr::Call(_, args, _) => args.iter().try_for_each(|a| check_supported(a, vis)),
        _ => expr.operands().try_for_each(|c| check_supported(c, vis)),
    }
}

pub fn const_int(expr: &Expr) -> Option<i128> {
    match expr {
        Expr::Number(n, _)
            if n.is_finite() && n.fract() == 0.0 && n.abs() <= SAFE_INT_MAX as f64 =>
        {
            Some(*n as i128)
        }
        Expr::Unary(UnOp::Neg, x, _) => const_int(x)?.checked_neg(),
        Expr::Typed(x, ..) => const_int(x),
        _ => None,
    }
}

pub fn split_conjuncts(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::Binary(BinOp::And, a, b, _) => [split_conjuncts(a), split_conjuncts(b)].concat(),
        _ => vec![expr],
    }
}

#[derive(Clone, Debug)]
pub enum SymVal {
    Int(LinForm),
    /// `None` = literal `val`; `Some(var)` = `var ^ !val` (`val == true` means `var`, `false` means `!var`).
    Bool(Option<String>, bool),
    Sym(String),
}

#[derive(Clone, Debug, Default)]
pub struct BranchState {
    pub domains: BTreeMap<String, VarDomain>,
    pub ineqs: Vec<LinearIneq>,
    pub bools: Vec<(String, bool)>,
    pub eqs: Vec<(String, String)>,
    pub neqs: Vec<(String, String)>,
    pub safe_checks: Vec<SafeArithCheck>,
    pub slots: Env,
}

impl BranchState {
    fn const_bool(&mut self, h: bool) {
        self.bools.extend([("$t".into(), h), ("$t".into(), true)]);
    }

    pub fn into_cert(self, ob: &str, m: Meta<'_>, root: CertNode) -> Certificate {
        Certificate {
            obligation: ob.into(),
            ir_digest: m.0.into(),
            claim_digest: m.1.into(),
            step_limit: m.2,
            checker_version: crate::CHECKER_VERSION,
            domains: self.domains.into_values().collect(),
            base_ineqs: self.ineqs,
            base_bools: self.bools,
            base_eqs: self.eqs,
            base_neqs: self.neqs,
            root,
        }
    }

    fn push_ineq(&mut self, x: &LinForm, y: &LinForm, strict: bool) -> Res<()> {
        self.ineqs.push(x.cmp_ineq(y, strict).ok_or("overflow")?);
        Ok(())
    }

    pub fn assume_expr(&mut self, expr: &Expr, old: &Env, neg: bool, vis: &mut usize) -> Res<()> {
        use BinOp::*;
        *vis += 1;
        match expr {
            Expr::Bool(b, _) => {
                self.const_bool(*b ^ neg);
                Ok(())
            }
            Expr::Unary(UnOp::Not, x, _) => self.assume_expr(x, old, !neg, vis),
            Expr::Binary(op, a, b, _) if (*op == And && !neg) || (*op == Or && neg) => {
                self.assume_expr(a, old, neg, vis)?;
                self.assume_expr(b, old, neg, vis)
            }
            Expr::Binary(op @ (Lt | Le | Gt | Ge | Eq | Ne), a, b, _) => {
                let (va, vb) = (self.eval_expr(a, old, vis)?, self.eval_expr(b, old, vis)?);
                let op = if !neg {
                    *op
                } else {
                    match *op {
                        Lt => Ge,
                        Le => Gt,
                        Gt => Le,
                        Ge => Lt,
                        Eq => Ne,
                        _ => Eq,
                    }
                };
                self.assume_cmp(op, va, vb)
            }
            Expr::Ident(n, _) => match self.slots.get(n).cloned() {
                Some(SymVal::Bool(Some(v), p)) => {
                    self.bools.push((v, p ^ neg));
                    Ok(())
                }
                Some(SymVal::Bool(None, b)) => {
                    self.const_bool(b ^ neg);
                    Ok(())
                }
                _ => Err(format!("non-boolean `{n}`")),
            },
            _ => Err("unsupported connective".into()),
        }
    }

    fn assume_cmp(&mut self, op: BinOp, va: SymVal, vb: SymVal) -> Res<()> {
        use BinOp::*;
        match (va, vb) {
            (SymVal::Int(la), SymVal::Int(lb)) => {
                self.require_fi(&la)?;
                self.require_fi(&lb)?;
                match op {
                    Le => self.push_ineq(&la, &lb, false),
                    Lt => self.push_ineq(&la, &lb, true),
                    Ge => self.push_ineq(&lb, &la, false),
                    Gt => self.push_ineq(&lb, &la, true),
                    Eq => self
                        .push_ineq(&la, &lb, false)
                        .and_then(|()| self.push_ineq(&lb, &la, false)),
                    _ => Err("disjunctive `!=`".into()),
                }
            }
            (SymVal::Bool(Some(v), p), SymVal::Bool(None, l))
            | (SymVal::Bool(None, l), SymVal::Bool(Some(v), p)) => {
                self.bools.push((v, (p == l) == (op == Eq)));
                Ok(())
            }
            (SymVal::Bool(a, pa), SymVal::Bool(b, pb)) if a == b => {
                self.const_bool((pa == pb) == (op == Eq));
                Ok(())
            }
            (SymVal::Sym(a), SymVal::Sym(b)) => {
                if op == Eq {
                    self.eqs.push((a, b));
                } else {
                    self.neqs.push((a, b));
                }
                Ok(())
            }
            _ => Err("unsupported comparison".into()),
        }
    }

    pub fn eval_expr(&mut self, expr: &Expr, old: &Env, vis: &mut usize) -> Res<SymVal> {
        *vis += 1;
        check_supported(expr, vis)?;
        match expr {
            Expr::Number(n, _) => Ok(SymVal::Int(LinForm(BTreeMap::new(), *n as i128))),
            Expr::Bool(b, _) => Ok(SymVal::Bool(None, *b)),
            Expr::Str(s, _) => Ok(SymVal::Sym(format!("str::{s}"))),
            Expr::EnumVariant {
                enum_name, variant, ..
            } => Ok(SymVal::Sym(format!("tag::{enum_name}::{variant}"))),
            Expr::Typed(inner, ..) => self.eval_expr(inner, old, vis),
            Expr::Ident(n, _) => match (self.slots.get(n), self.domains.get(n)) {
                (Some(v), _) => Ok(v.clone()),
                (None, Some(d)) if d.proven_finite => {
                    Ok(SymVal::Int(LinForm(BTreeMap::from([(n.clone(), 1)]), 0)))
                }
                (None, Some(_)) => Err(format!("`{n}` lacks finiteness (NaN)")),
                _ => Ok(SymVal::Sym(n.clone())),
            },
            Expr::Call(n, args, _) if n == "old" && args.len() == 1 => match &args[0] {
                Expr::Ident(s, _) => old
                    .get(s)
                    .cloned()
                    .ok_or_else(|| format!("unknown `old({s})`")),
                _ => Err("`old` needs bare slot".into()),
            },
            Expr::Unary(UnOp::Neg, x, _) => match self.eval_expr(x, old, vis)? {
                SymVal::Int(f) => Ok(SymVal::Int(
                    LinForm::default().add_scaled(&f, -1).ok_or("overflow")?,
                )),
                _ => Err("neg on non-number".into()),
            },
            Expr::Unary(UnOp::Not, x, _) => match self.eval_expr(x, old, vis)? {
                SymVal::Bool(v, p) => Ok(SymVal::Bool(v, !p)),
                _ => Err("not on non-bool".into()),
            },
            Expr::Binary(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul), a, b, _) => {
                let (SymVal::Int(la), SymVal::Int(lb)) =
                    (self.eval_expr(a, old, vis)?, self.eval_expr(b, old, vis)?)
                else {
                    return Err("non-int".into());
                };
                self.require_fi(&la)?;
                self.require_fi(&lb)?;
                self.record_safe(*op, &la, &lb)?;
                let out = match op {
                    BinOp::Add => la.add_scaled(&lb, 1),
                    BinOp::Sub => la.add_scaled(&lb, -1),
                    BinOp::Mul if lb.0.is_empty() => LinForm::default().add_scaled(&la, lb.1),
                    BinOp::Mul if la.0.is_empty() => LinForm::default().add_scaled(&lb, la.1),
                    _ => return Err("unsupported: nonlinear `*`".into()),
                };
                Ok(SymVal::Int(out.ok_or("overflow")?))
            }
            _ => Err("outside linear fragment".into()),
        }
    }

    fn require_fi(&self, form: &LinForm) -> Res<()> {
        for v in form.0.keys() {
            match self.domains.get(v) {
                Some(d) if d.proven_finite && d.proven_integral => {}
                Some(d) if !d.proven_finite => return Err(format!("`{v}` lacks finiteness (NaN)")),
                _ => return Err(format!("`{v}` lacks integrality")),
            }
        }
        Ok(())
    }

    fn form_bounds(&self, form: &LinForm) -> Option<(i128, i128)> {
        let (mut lo, mut hi) = (form.1, form.1);
        for (v, &c) in &form.0 {
            let ((ilo, ihi), d) = (infer_bounds(&self.ineqs, v), self.domains.get(v)?);
            let vlo = ilo.into_iter().chain(d.bounds.map(|b| b.0)).max()?;
            let vhi = ihi.into_iter().chain(d.bounds.map(|b| b.1)).min()?;
            let (p1, p2) = (vlo.checked_mul(c)?, vhi.checked_mul(c)?);
            (lo, hi) = (lo.checked_add(p1.min(p2))?, hi.checked_add(p1.max(p2))?);
        }
        Some((lo, hi))
    }

    fn record_safe(&mut self, op: BinOp, la: &LinForm, lb: &LinForm) -> Res<()> {
        let msg = "cannot prove binary64 safe-integer bound ±(2^53 - 1)";
        let (lhs, rhs) = (
            self.form_bounds(la).ok_or(msg)?,
            self.form_bounds(lb).ok_or(msg)?,
        );
        let (lhs, rhs, aop, out, lhs_form, rhs_form) = match op {
            BinOp::Add => (
                lhs,
                rhs,
                ArithOp::Add,
                lhs.0.checked_add(rhs.0).zip(lhs.1.checked_add(rhs.1)),
                la,
                lb,
            ),
            BinOp::Sub => (
                lhs,
                rhs,
                ArithOp::Sub,
                lhs.0.checked_sub(rhs.1).zip(lhs.1.checked_sub(rhs.0)),
                la,
                lb,
            ),
            _ => {
                let (var_b, var_f, const_b, const_f, k) = if lb.0.is_empty() {
                    (lhs, la, rhs, lb, lb.1)
                } else {
                    (rhs, lb, lhs, la, la.1)
                };
                let p = var_b.0.checked_mul(k).zip(var_b.1.checked_mul(k));
                (
                    var_b,
                    const_b,
                    ArithOp::MulConst(k),
                    p.map(|(x, y)| (x.min(y), x.max(y))),
                    var_f,
                    const_f,
                )
            }
        };
        let out = out.ok_or(msg)?;
        let ok = [lhs.0, lhs.1, rhs.0, rhs.1, out.0, out.1]
            .into_iter()
            .all(|v| (SAFE_INT_MIN..=SAFE_INT_MAX).contains(&v));
        if !ok {
            return Err(msg.into());
        }
        let lv = lhs_form
            .0
            .keys()
            .next()
            .or_else(|| self.domains.keys().next())
            .cloned()
            .unwrap_or_else(|| "$c".into());
        self.domains
            .entry(lv.clone())
            .or_insert_with(|| mk_dom(&lv, true, true, Some(lhs)));
        let rv = rhs_form.0.keys().next().cloned();
        self.safe_checks.push(SafeArithCheck {
            op: aop,
            lhs_var: lv,
            rhs_var: rv,
            lhs,
            rhs,
            out,
        });
        Ok(())
    }

    pub fn exec(
        &self,
        stmts: &[Stmt],
        old: &Env,
        bg: &mut Budget,
        mut hook: impl FnMut(&Self, &str, &[Expr], &mut Budget) -> bool + Copy,
    ) -> Res<Vec<Self>> {
        let mut states = vec![self.clone()];
        for stmt in stmts {
            bg.0 += 1;
            bg.1 = bg.1.checked_sub(1).ok_or("step budget exhausted")?;
            let mut next = Vec::new();
            for mut st in states {
                match stmt {
                    Stmt::Assign { target, expr, .. }
                    | Stmt::Let {
                        name: target, expr, ..
                    } => {
                        let val = st.eval_expr(expr, old, &mut bg.0)?;
                        st.slots.insert(target.clone(), val);
                        next.push(st);
                    }
                    Stmt::If {
                        cond,
                        then,
                        otherwise,
                        ..
                    } => {
                        for (br, neg) in [(then, false), (otherwise, true)] {
                            let mut b = st.clone();
                            b.assume_expr(cond, old, neg, &mut bg.0)?;
                            next.extend(b.exec(br, old, bg, hook)?);
                        }
                    }
                    Stmt::Send { target, .. } => {
                        st.slots.remove(target);
                        next.push(st);
                    }
                    Stmt::Call {
                        action: name, args, ..
                    }
                    | Stmt::Command { name, args, .. } => {
                        if !hook(&st, name, args, bg) {
                            return Err("requires undischarged".into());
                        }
                        if let Stmt::Call { body, .. } = stmt {
                            next.extend(st.exec(body, old, bg, hook)?);
                        } else {
                            next.push(st);
                        }
                    }
                    Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => next.push(st),
                    Stmt::Match { .. } | Stmt::MatchArms { .. } => {
                        return Err("match outside linear fragment".into())
                    }
                }
            }
            states = next;
        }
        Ok(states)
    }

    pub fn prove_all(
        &self,
        goal: &Expr,
        (old, pre, m): (&Env, &str, Meta<'_>),
        bg: &mut Budget,
        out: &mut Vec<Certificate>,
    ) -> Res<()> {
        for (i, c) in split_conjuncts(goal).into_iter().enumerate() {
            let ob = format!("{pre}::c{i}");
            if let Expr::Binary(BinOp::Eq, a, b, sp) = c {
                let mut p = self.clone();
                if matches!(
                    (
                        p.eval_expr(a, old, &mut bg.0),
                        p.eval_expr(b, old, &mut bg.0)
                    ),
                    (Ok(SymVal::Int(_)), Ok(SymVal::Int(_)))
                ) {
                    for (op, suf) in [(BinOp::Le, "le"), (BinOp::Ge, "ge")] {
                        let sub = Expr::Binary(op, a.clone(), b.clone(), *sp);
                        out.push(self.prove(&sub, (old, &format!("{ob}::{suf}"), m), bg)?);
                    }
                    continue;
                }
            }
            out.push(self.prove(c, (old, &ob, m), bg)?);
        }
        Ok(())
    }

    pub fn prove(
        &self,
        goal: &Expr,
        (old, ob, m): (&Env, &str, Meta<'_>),
        bg: &mut Budget,
    ) -> Res<Certificate> {
        let mut r = self.clone();
        r.assume_expr(goal, old, true, &mut bg.0)?;
        let mut bm: BTreeMap<&str, u8> = BTreeMap::new();
        let bc = r.bools.iter().find_map(|(v, b)| {
            let e = bm.entry(v.as_str()).or_insert(0);
            *e |= 1 + u8::from(!*b);
            (*e == 3).then(|| v.clone())
        });
        let fin = |k: &String| !r.domains.get(k).is_some_and(|d| !d.proven_finite);
        let ec = r
            .neqs
            .iter()
            .find(|(a, b)| fin(a) && fin(b) && (a == b || reachable(&r.eqs, a, b)));
        let node = if let Some(v) = bc {
            CertNode::BoolContradiction(v)
        } else if let Some((a, b)) = ec.cloned() {
            CertNode::Equality(a, b)
        } else if let Some(w) = solve_farkas(&r.ineqs, &mut bg.1) {
            CertNode::Farkas(w)
        } else {
            return Err(format!("could not certify `{ob}`"));
        };
        let sc = std::mem::take(&mut r.safe_checks);
        let root = if sc.is_empty() {
            node
        } else {
            CertNode::SafeArith(sc, Box::new(node))
        };
        let cert = r.into_cert(ob, m, root);
        contract_certify_validator::validate(&cert).map_err(|e| format!("validator: {e}"))?;
        Ok(cert)
    }
}

fn mk_dom(n: &str, f: bool, i: bool, b: Option<(i128, i128)>) -> VarDomain {
    VarDomain {
        name: n.into(),
        proven_finite: f,
        proven_integral: i,
        bounds: b,
    }
}

fn reachable(eqs: &[(String, String)], start: &str, goal: &str) -> bool {
    let (mut seen, mut st) = (BTreeSet::from([start]), vec![start]);
    while let Some(c) = st.pop() {
        for (a, b) in eqs {
            let n = if a == c {
                b.as_str()
            } else if b == c {
                a.as_str()
            } else {
                continue;
            };
            if n == goal {
                return true;
            }
            if seen.insert(n) {
                st.push(n);
            }
        }
    }
    false
}

pub fn pre_state_for_action(comp: &Component, a: &Action, caps: &BTreeSet<String>) -> BranchState {
    let mut st = BranchState::default();
    for s in &comp.states {
        let n = format!("pre_{}", s.name);
        let v = if matches!(&s.expr, Expr::Bool(..)) {
            SymVal::Bool(Some(n), true)
        } else if const_int(&s.expr).is_some() {
            st.domains.insert(n.clone(), mk_dom(&n, true, true, None));
            SymVal::Int(LinForm(BTreeMap::from([(n, 1)]), 0))
        } else {
            SymVal::Sym(n)
        };
        st.slots.insert(s.name.clone(), v);
    }
    for p in &a.params {
        let cap =
            p.name.starts_with(['@']) || p.name.starts_with("capture_") || caps.contains(&p.name);
        let v = match &p.ty {
            Some(TypeExpr::Named(n, _)) if n == "bool" => SymVal::Bool(Some(p.name.clone()), true),
            Some(TypeExpr::Named(n, _)) if n != "number" => SymVal::Sym(p.name.clone()),
            ty => {
                st.domains.insert(
                    p.name.clone(),
                    mk_dom(&p.name, !cap && ty.is_some(), false, None),
                );
                SymVal::Int(LinForm(BTreeMap::from([(p.name.clone(), 1)]), 0))
            }
        };
        st.slots.insert(p.name.clone(), v);
    }
    st
}
