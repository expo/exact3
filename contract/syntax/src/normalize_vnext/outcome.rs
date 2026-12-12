//! Lexically hygienic `Outcome` rewriting and gated-resource `when` hoisting (`LLP 1223.001` D6).

use crate::ast::vnext::{OutcomeSubject, OutcomeVariant};
use crate::ast::{
    BinOp, Binding, Component, Expr, Node, ShapeDecl, Stmt, TemplatePart, TypeExpr, UnOp,
};
use crate::Span;
use std::collections::{BTreeMap, BTreeSet};

struct OutcomeCtx {
    res_gates: BTreeMap<String, Option<Expr>>,
    /// Resources whose declared record shape defines a field named `"ok"` or `"err"`.
    /// Field access (`r.ok`, `r.err`) on those resources reads the record field rather than
    /// hijacking it for an `Outcome` projection (`r is Ok` / `match r` / `failure(r)` remain).
    res_shape_fields: BTreeMap<String, (bool, bool)>,
    muts: BTreeSet<String>,
    shadowed: BTreeSet<String>,
    used_gates: BTreeSet<String>,
}

/// Hoist gated resource `when cond` into the declaring component's `derives` (`__gate_<r>`)
/// strictly on demand when `r` is observed via `Outcome` (`r.ok`, `r is Ok|Idle`, `match r`),
/// then rewrite unshadowed `.ok`, `.err`, `is Variant`, and attach `OutcomeSubject` metadata.
/// Pay-for-what-you-use (`P9`): gated resources without `Outcome` readers emit 0 extra derives.
pub(super) fn rewrite_component_outcomes(c: &mut Component, shapes: &[ShapeDecl]) {
    let res_gates: BTreeMap<String, Option<Expr>> = c
        .resources
        .iter()
        .map(|r| {
            let gate_ref = r
                .gate
                .as_ref()
                .map(|_| Expr::Ident(format!("__gate_{}", r.name), r.span));
            (r.name.clone(), gate_ref)
        })
        .collect();
    let res_shape_fields: BTreeMap<String, (bool, bool)> = c
        .resources
        .iter()
        .filter(|r| r.pages.is_none())
        .filter_map(|r| {
            let TypeExpr::Named(shape_name, _) = &r.shape else {
                return None;
            };
            let shape = shapes.iter().find(|s| s.name == *shape_name)?;
            let has_ok = shape.fields.iter().any(|f| f.name == "ok");
            let has_err = shape.fields.iter().any(|f| f.name == "err");
            (has_ok || has_err).then(|| (r.name.clone(), (has_ok, has_err)))
        })
        .collect();
    let muts: BTreeSet<String> = c.mutations.iter().map(|m| m.name.clone()).collect();
    if res_gates.is_empty() && muts.is_empty() {
        return;
    }

    let mut ctx = OutcomeCtx {
        res_gates,
        res_shape_fields,
        muts,
        shadowed: BTreeSet::new(),
        used_gates: BTreeSet::new(),
    };
    for s in &mut c.states {
        rewrite_outcome_expr(&mut s.expr, &mut ctx);
    }
    for p in &mut c.provides {
        rewrite_outcome_expr(&mut p.expr, &mut ctx);
    }
    for d in &mut c.derives {
        rewrite_outcome_expr(&mut d.expr, &mut ctx);
    }
    for r in &mut c.resources {
        if let Some(pages) = &mut r.pages {
            ctx.shadowed.insert(pages.page.clone());
            ctx.shadowed.extend(pages.prev.iter().cloned());
            rewrite_outcome_expr(&mut pages.next, &mut ctx);
            ctx.shadowed.clear();
            ctx.shadowed.insert(pages.cursor.clone());
        }
        for a in &mut r.args {
            rewrite_outcome_expr(a, &mut ctx);
        }
        ctx.shadowed.clear();
        if let Some(g) = &mut r.gate {
            rewrite_outcome_expr(g, &mut ctx);
        }
    }
    for a in &mut c.actions {
        let mut added = Vec::new();
        for p in &a.params {
            if ctx.shadowed.insert(p.name.clone()) {
                added.push(p.name.clone());
            }
        }
        rewrite_outcome_stmts(&mut a.body, &mut ctx);
        for p in added {
            ctx.shadowed.remove(&p);
        }
    }
    for t in &mut c.tasks {
        if let Some(g) = &mut t.gate {
            rewrite_outcome_expr(g, &mut ctx);
        }
        if let Some(k) = &mut t.key {
            rewrite_outcome_expr(k, &mut ctx);
        }
    }
    rewrite_outcome_nodes(&mut c.view, &mut ctx);

    // Only hoist `when cond` into `derive __gate_<r>` for gated resources actually observed
    // by `Outcome` constructs (`P9`: zero extra bytes or unconditional boot eval otherwise).
    if !ctx.used_gates.is_empty() {
        let mut hoisted_gates = Vec::new();
        for r in &mut c.resources {
            if !ctx.used_gates.contains(&r.name) {
                continue;
            }
            if let Some(gate_expr) = r.gate.take() {
                let gname = format!("__gate_{}", r.name);
                if !c.derives.iter().any(|d| d.name == gname) {
                    hoisted_gates.push(Binding {
                        name: gname.clone(),
                        expr: gate_expr,
                        span: r.span,
                    });
                }
                r.gate = Some(Expr::Ident(gname, r.span));
            }
        }
        c.derives.extend(hoisted_gates);
    }
}

fn outcome_subject_for(subject: &Expr, ctx: &mut OutcomeCtx) -> Option<Box<OutcomeSubject>> {
    let Expr::Ident(name, _) = subject else {
        return None;
    };
    if ctx.shadowed.contains(name.as_str()) {
        return None;
    }
    if let Some(gate) = ctx.res_gates.get(name.as_str()).cloned() {
        if gate.is_some() {
            ctx.used_gates.insert(name.clone());
        }
        return Some(Box::new(OutcomeSubject {
            name: name.clone(),
            is_mutation: false,
            gate: gate.map(Box::new),
        }));
    }
    if ctx.muts.contains(name.as_str()) {
        return Some(Box::new(OutcomeSubject {
            name: name.clone(),
            is_mutation: true,
            gate: None,
        }));
    }
    None
}

fn rewrite_outcome_expr(e: &mut Expr, ctx: &mut OutcomeCtx) {
    match e {
        Expr::Member(obj, field, span) => {
            let sp = *span;
            if let Expr::Ident(name, nspan) = obj.as_ref() {
                let nspan = *nspan;
                let name = name.clone();
                if !ctx.shadowed.contains(name.as_str()) {
                    if let Some(gate) = ctx.res_gates.get(name.as_str()).cloned() {
                        let (has_ok_field, has_err_field) = ctx
                            .res_shape_fields
                            .get(name.as_str())
                            .copied()
                            .unwrap_or((false, false));
                        if field == "ok" && !has_ok_field {
                            if gate.is_some() {
                                ctx.used_gates.insert(name.clone());
                            }
                            let ready = resource_ok_cond(&name, gate.as_ref(), nspan);
                            *e = Expr::Ternary(
                                Box::new(ready),
                                Box::new(Expr::Some(Box::new(Expr::Ident(name, nspan)), sp)),
                                Box::new(Expr::None(sp)),
                                sp,
                            );
                            return;
                        }
                        if field == "err" && !has_err_field {
                            *e = Expr::Call("failure".into(), vec![Expr::Ident(name, nspan)], sp);
                            return;
                        }
                    } else if ctx.muts.contains(name.as_str()) {
                        if field == "ok" {
                            *e = Expr::Ident(name, nspan);
                            return;
                        }
                        if field == "err" {
                            *e = Expr::Call("failure".into(), vec![Expr::Ident(name, nspan)], sp);
                            return;
                        }
                    }
                }
            }
            rewrite_outcome_expr(obj, ctx);
        }
        Expr::OutcomeIs {
            subject,
            variant,
            span,
        } => {
            let sp = *span;
            let variant = *variant;
            if let Expr::Ident(name, nspan) = subject.as_ref() {
                let nspan = *nspan;
                let name = name.clone();
                if !ctx.shadowed.contains(name.as_str()) {
                    if let Some(gate) = ctx.res_gates.get(name.as_str()).cloned() {
                        if gate.is_some()
                            && matches!(variant, OutcomeVariant::Ok | OutcomeVariant::Idle)
                        {
                            ctx.used_gates.insert(name.clone());
                        }
                        *e = lower_resource_outcome_is(&name, gate.as_ref(), variant, nspan, sp);
                        return;
                    }
                    if ctx.muts.contains(name.as_str()) {
                        *e = lower_mutation_outcome_is(&name, variant, nspan, sp);
                        return;
                    }
                }
            }
            // Leave non-resource/shadowed `OutcomeIs` intact so `contract-types` refuses
            // it loudly with `type-outcome-subject` (`LLP 1223.001` D6).
            rewrite_outcome_expr(subject, ctx);
        }
        Expr::EnumMatch {
            subject,
            outcome,
            arms,
            ..
        } => {
            if outcome.is_none() {
                *outcome = outcome_subject_for(subject, ctx);
            }
            rewrite_outcome_expr(subject, ctx);
            for arm in arms {
                let mut added = Vec::new();
                for b in arm.pattern.bindings() {
                    if b != "_" && ctx.shadowed.insert(b.clone()) {
                        added.push(b.clone());
                    }
                }
                rewrite_outcome_expr(&mut arm.body, ctx);
                for b in added {
                    ctx.shadowed.remove(&b);
                }
            }
        }
        Expr::Match {
            subject,
            var,
            some,
            none,
            ..
        } => {
            rewrite_outcome_expr(subject, ctx);
            let inserted = ctx.shadowed.insert(var.clone());
            rewrite_outcome_expr(some, ctx);
            if inserted {
                ctx.shadowed.remove(var);
            }
            rewrite_outcome_expr(none, ctx);
        }
        Expr::Let {
            name, value, body, ..
        } => {
            rewrite_outcome_expr(value, ctx);
            let inserted = ctx.shadowed.insert(name.clone());
            rewrite_outcome_expr(body, ctx);
            if inserted {
                ctx.shadowed.remove(name);
            }
        }
        Expr::Arrow { params, body, .. } => {
            let mut added = Vec::new();
            for p in params {
                if ctx.shadowed.insert(p.clone()) {
                    added.push(p.clone());
                }
            }
            rewrite_outcome_expr(body, ctx);
            for p in added {
                ctx.shadowed.remove(&p);
            }
        }
        Expr::Call(_, args, _) | Expr::List(args, _) | Expr::EnumVariant { args, .. } => {
            for a in args {
                rewrite_outcome_expr(a, ctx);
            }
        }
        Expr::RecordUpdate { base, fields, .. } => {
            rewrite_outcome_expr(base, ctx);
            for a in fields {
                rewrite_outcome_expr(a, ctx);
            }
        }
        Expr::Template(parts, _) => {
            for p in parts {
                if let TemplatePart::Expr(inner) = p {
                    rewrite_outcome_expr(inner, ctx);
                }
            }
        }
        Expr::Some(inner, _)
        | Expr::Unary(_, inner, _)
        | Expr::NamedArg(_, inner, _)
        | Expr::ParseId { expr: inner, .. }
        | Expr::Typed(inner, _, _) => rewrite_outcome_expr(inner, ctx),
        Expr::Binary(_, a, b, _) => {
            rewrite_outcome_expr(a, ctx);
            rewrite_outcome_expr(b, ctx);
        }
        Expr::Ternary(c, a, b, _) => {
            rewrite_outcome_expr(c, ctx);
            rewrite_outcome_expr(a, ctx);
            rewrite_outcome_expr(b, ctx);
        }
        Expr::Number(..)
        | Expr::Str(..)
        | Expr::Bool(..)
        | Expr::None(_)
        | Expr::Hole(_)
        | Expr::Ident(..) => {}
    }
}

fn lower_resource_outcome_is(
    name: &str,
    gate: Option<&Expr>,
    variant: OutcomeVariant,
    nspan: Span,
    sp: Span,
) -> Expr {
    match variant {
        OutcomeVariant::Pending => {
            Expr::Call("pending".into(), vec![Expr::Ident(name.into(), nspan)], sp)
        }
        OutcomeVariant::Failed => {
            Expr::Call("failed".into(), vec![Expr::Ident(name.into(), nspan)], sp)
        }
        OutcomeVariant::Ok => resource_ok_cond(name, gate, sp),
        OutcomeVariant::Idle => match gate {
            Some(g) => Expr::Unary(UnOp::Not, Box::new(g.clone()), sp),
            None => Expr::Bool(false, sp),
        },
    }
}

fn lower_mutation_outcome_is(name: &str, variant: OutcomeVariant, nspan: Span, sp: Span) -> Expr {
    let is_some = Expr::Match {
        subject: Box::new(Expr::Ident(name.into(), nspan)),
        var: "__v".into(),
        some: Box::new(Expr::Bool(true, sp)),
        none: Box::new(Expr::Bool(false, sp)),
        span: sp,
    };
    let not_pend = Expr::Unary(
        UnOp::Not,
        Box::new(Expr::Call(
            "pending".into(),
            vec![Expr::Ident(name.into(), nspan)],
            sp,
        )),
        sp,
    );
    let not_fail = Expr::Unary(
        UnOp::Not,
        Box::new(Expr::Call(
            "failed".into(),
            vec![Expr::Ident(name.into(), nspan)],
            sp,
        )),
        sp,
    );
    let settled = Expr::Binary(BinOp::And, Box::new(not_pend), Box::new(not_fail), sp);
    match variant {
        OutcomeVariant::Pending => {
            Expr::Call("pending".into(), vec![Expr::Ident(name.into(), nspan)], sp)
        }
        OutcomeVariant::Failed => {
            Expr::Call("failed".into(), vec![Expr::Ident(name.into(), nspan)], sp)
        }
        OutcomeVariant::Ok => Expr::Binary(BinOp::And, Box::new(settled), Box::new(is_some), sp),
        OutcomeVariant::Idle => Expr::Binary(
            BinOp::And,
            Box::new(settled),
            Box::new(Expr::Unary(UnOp::Not, Box::new(is_some), sp)),
            sp,
        ),
    }
}

fn resource_ok_cond(name: &str, gate: Option<&Expr>, sp: Span) -> Expr {
    let not_pend = Expr::Unary(
        UnOp::Not,
        Box::new(Expr::Call(
            "pending".into(),
            vec![Expr::Ident(name.to_string(), sp)],
            sp,
        )),
        sp,
    );
    let not_fail = Expr::Unary(
        UnOp::Not,
        Box::new(Expr::Call(
            "failed".into(),
            vec![Expr::Ident(name.to_string(), sp)],
            sp,
        )),
        sp,
    );
    let ready = Expr::Binary(BinOp::And, Box::new(not_pend), Box::new(not_fail), sp);
    match gate {
        Some(g) => Expr::Binary(BinOp::And, Box::new(g.clone()), Box::new(ready), sp),
        None => ready,
    }
}

fn rewrite_outcome_stmts(stmts: &mut [Stmt], ctx: &mut OutcomeCtx) {
    let mut block_added = Vec::new();
    for s in stmts {
        match s {
            Stmt::Let { name, expr, .. } => {
                rewrite_outcome_expr(expr, ctx);
                if ctx.shadowed.insert(name.clone()) {
                    block_added.push(name.clone());
                }
            }
            Stmt::Assign { expr, .. } => {
                rewrite_outcome_expr(expr, ctx);
            }
            Stmt::Command { args, .. } | Stmt::Send { args, .. } => {
                for a in args {
                    rewrite_outcome_expr(a, ctx);
                }
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                rewrite_outcome_expr(cond, ctx);
                rewrite_outcome_stmts(then, ctx);
                rewrite_outcome_stmts(otherwise, ctx);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                rewrite_outcome_expr(subject, ctx);
                let inserted = ctx.shadowed.insert(some.0.clone());
                rewrite_outcome_stmts(&mut some.1, ctx);
                if inserted {
                    ctx.shadowed.remove(&some.0);
                }
                rewrite_outcome_stmts(none, ctx);
            }
            Stmt::MatchArms {
                subject,
                outcome,
                arms,
                ..
            } => {
                if outcome.is_none() {
                    *outcome = outcome_subject_for(subject, ctx);
                }
                rewrite_outcome_expr(subject, ctx);
                for arm in arms {
                    let mut added = Vec::new();
                    for b in arm.pattern.bindings() {
                        if b != "_" && ctx.shadowed.insert(b.clone()) {
                            added.push(b.clone());
                        }
                    }
                    rewrite_outcome_stmts(&mut arm.body, ctx);
                    for b in added {
                        ctx.shadowed.remove(&b);
                    }
                }
            }
            Stmt::Call { args, body, .. } => {
                for a in args {
                    rewrite_outcome_expr(a, ctx);
                }
                rewrite_outcome_stmts(body, ctx);
            }
            Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => {}
        }
    }
    for n in block_added {
        ctx.shadowed.remove(&n);
    }
}

fn rewrite_outcome_nodes(nodes: &mut [Node], ctx: &mut OutcomeCtx) {
    for n in nodes {
        match n {
            Node::Element {
                positional,
                attrs,
                children,
                ..
            } => {
                for p in positional {
                    rewrite_outcome_expr(p, ctx);
                }
                for a in attrs {
                    rewrite_outcome_expr(&mut a.value, ctx);
                }
                rewrite_outcome_nodes(children, ctx);
            }
            Node::Use { args, children, .. } => {
                for a in args {
                    rewrite_outcome_expr(&mut a.value, ctx);
                }
                rewrite_outcome_nodes(children, ctx);
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                rewrite_outcome_expr(cond, ctx);
                rewrite_outcome_nodes(then, ctx);
                rewrite_outcome_nodes(otherwise, ctx);
            }
            Node::Each {
                var,
                index,
                list,
                key,
                body,
                ..
            } => {
                rewrite_outcome_expr(list, ctx);
                let mut added = Vec::new();
                if ctx.shadowed.insert(var.clone()) {
                    added.push(var.clone());
                }
                if let Some(idx) = index {
                    if ctx.shadowed.insert(idx.clone()) {
                        added.push(idx.clone());
                    }
                }
                rewrite_outcome_expr(key, ctx);
                rewrite_outcome_nodes(body, ctx);
                for b in added {
                    ctx.shadowed.remove(&b);
                }
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                rewrite_outcome_expr(subject, ctx);
                let inserted = ctx.shadowed.insert(some.0.clone());
                rewrite_outcome_nodes(&mut some.1, ctx);
                if inserted {
                    ctx.shadowed.remove(&some.0);
                }
                rewrite_outcome_nodes(none, ctx);
            }
            Node::MatchArms {
                subject,
                outcome,
                arms,
                ..
            } => {
                if outcome.is_none() {
                    *outcome = outcome_subject_for(subject, ctx);
                }
                rewrite_outcome_expr(subject, ctx);
                for arm in arms {
                    let mut added = Vec::new();
                    for b in arm.pattern.bindings() {
                        if b != "_" && ctx.shadowed.insert(b.clone()) {
                            added.push(b.clone());
                        }
                    }
                    rewrite_outcome_nodes(&mut arm.body, ctx);
                    for b in added {
                        ctx.shadowed.remove(&b);
                    }
                }
            }
            Node::Let {
                name, value, body, ..
            } => {
                rewrite_outcome_expr(value, ctx);
                let inserted = ctx.shadowed.insert(name.clone());
                rewrite_outcome_nodes(body, ctx);
                if inserted {
                    ctx.shadowed.remove(name);
                }
            }
            Node::WithStyle { attrs, body, .. } => {
                for a in attrs {
                    rewrite_outcome_expr(&mut a.value, ctx);
                }
                rewrite_outcome_nodes(body, ctx);
            }
            Node::Section {
                attrs, when, body, ..
            } => {
                for a in attrs {
                    rewrite_outcome_expr(&mut a.value, ctx);
                }
                if let Some(w) = when {
                    rewrite_outcome_expr(w, ctx);
                }
                rewrite_outcome_nodes(body, ctx);
            }
            Node::Children { .. } | Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {}
        }
    }
}
